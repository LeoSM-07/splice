#!/usr/bin/env python3
"""Render Splice's Open Graph / social-share artwork from the HTML templates in this folder.

    web/og/render.py              # every output
    web/og/render.py og-b avatar  # just the named targets
    web/og/render.py --list       # show target names

Requires python3 and a local Chrome/Chromium (set CHROME to its binary; common macOS, Linux and
Homebrew locations are tried). No Python packages. The templates pull their colours from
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

# name -> (template, output, width, height). Variant A is the default og:image; B and C are
# alternates to pick from (scripts/web-build.sh ships all three).
TARGETS = {
    "og-a": ("og-a.html", "og-image.png", 1200, 630),
    "og-b": ("og-b.html", "og-image-b.png", 1200, 630),
    "og-c": ("og-c.html", "og-image-c.png", 1200, 630),
    "avatar": ("avatar.html", "avatar.png", 1024, 1024),
    "touch": ("apple-touch-icon.html", "apple-touch-icon.png", 180, 180),
}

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


def find_chrome() -> str:
    override = os.environ.get("CHROME")
    for path in ([override] if override else []) + CHROME_CANDIDATES:
        if path and Path(path).is_file() and os.access(path, os.X_OK):
            return path
    sys.exit("render.py: no Chrome/Chromium found; set CHROME=/path/to/chrome")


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


def screenshot(chrome: str, profile: Path, url: str, out: Path, width: int, height: int, transparent: bool = False) -> None:
    if out.exists():
        out.unlink()
    cmd = [
        chrome,
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--force-device-scale-factor=1",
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


def write_ico(path: Path, pngs: list[tuple[int, bytes]]) -> None:
    """Pack PNG blobs into a Windows .ico (PNG-compressed entries, supported everywhere)."""
    header = struct.pack("<HHH", 0, 1, len(pngs))
    entries, data, offset = b"", b"", 6 + 16 * len(pngs)
    for size, blob in pngs:
        entries += struct.pack("<BBBBHHII", size & 0xFF, size & 0xFF, 0, 0, 1, 32, len(blob), offset)
        data += blob
        offset += len(blob)
    path.write_bytes(header + entries + data)


def render_favicons(chrome: str, profile: Path, tmp: Path) -> None:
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
        png = tmp / f"favicon-{size}.png"
        screenshot(chrome, profile, svg.as_uri(), png, size, size, transparent=True)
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
            screenshot(chrome, profile, page.as_uri(), HERE / output, width, height)
            print(f"wrote web/og/{output} ({width}x{height})")
        if "all" in wanted or "favicons" in wanted:
            render_favicons(chrome, profile, tmp)
            print("wrote web/og/favicon.svg, favicon.ico, favicon-16x16.png, favicon-32x32.png")


if __name__ == "__main__":
    main()
